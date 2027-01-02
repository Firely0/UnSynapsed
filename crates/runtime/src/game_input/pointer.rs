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
        let Some(offset) = self.routing.wheel_remainder(b, horizontal) else {
            return Change::Pass;
        };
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
    fn right_tilt_can_send_num_lock_without_a_global_pointer_rule() -> anyhow::Result<()> {
        for pid in [0x003e, 0x003f, 0x0040, 0x0044, 0x0045] {
            let p = &PRODUCTS[&pid];
            let mut set = Profiles::default();
            set.entries.get_mut("Default").unwrap()[0].insert(
                "ScrollRight".into(),
                Assignment {
                    binding: Binding {
                        value: 0x53,
                        ..Binding::new(ActionKind::Shortcut)
                    },
                    name: None,
                },
            );
            let config = Config::physical_buttons(p, Some(&set), &[])?;
            assert_eq!(config.assigned().len(), 1);
            assert!(config.uses(Button::RightTilt as u8));
            assert!(config.presses(0x53));
            for source in [Button::LeftTilt, Button::Forward, Button::Up, Button::Down] {
                assert!(!config.uses(source as u8));
            }
            assert!(Config::reviewed(p, Some(&set), &[])?.empty());
        }
        Ok(())
    }

    #[test]
    fn scoped_tilt_uses_the_same_actions_as_other_wheel_steps() -> anyhow::Result<()> {
        use crate::bindings::{Sequence, Step};
        let macros = [Sequence {
            name: "Example".into(),
            steps: vec![Step::Down(27), Step::Delay(20), Step::Up(27)],
        }];
        for p in PRODUCTS
            .values()
            .filter(|p| crate::game_keys::mouse_ports::tilt(p.pid))
        {
            for (kind, value) in [
                (ActionKind::Shortcut, 6),
                (ActionKind::Mouse, 4),
                (ActionKind::Media, 0xe2),
                (ActionKind::MacroRepeat, 0),
            ] {
                let mut set = Profiles::default();
                let layer = &mut set.entries.get_mut("Default").unwrap()[0];
                let action = Assignment {
                    binding: Binding {
                        value,
                        mods: u8::from(kind == ActionKind::Shortcut),
                        ..Binding::new(kind)
                    },
                    name: (kind == ActionKind::MacroRepeat).then(|| macros[0].name.clone()),
                };
                for id in ["ScrollLeft", "ScrollRight"] {
                    layer.insert(id.into(), action.clone());
                }
                assert!(set.validate(), "{} {kind:?}", p.name);
                let config = Config::physical_buttons(p, Some(&set), &macros)?;
                assert_eq!(
                    config.assigned().len(),
                    2,
                    "{} {kind:?} {:?}",
                    p.name,
                    config.skipped()
                );
                assert!(
                    config.uses(Button::LeftTilt as u8) && config.uses(Button::RightTilt as u8)
                );
                assert_eq!(config.presses(27), kind == ActionKind::MacroRepeat);
            }
        }
        Ok(())
    }

    #[test]
    fn epic_chroma_new_buttons_never_become_a_desktop_or_linked_number_row() {
        use crate::{
            catalog::units::Unit,
            game_keys::mouse_ports::{EPIC_DOCK as DOCK, EPIC_WIRED as WIRED},
            games::Game,
        };
        for pid in [WIRED, DOCK] {
            let p = &PRODUCTS[&pid];
            let mut set = Profiles::default();
            let layer = &mut set.entries.get_mut("Default").unwrap()[0];
            for (id, value) in [("RightClick", 4), ("KEY_1", 6), ("KEY_EQUAL", 7)] {
                layer.insert(
                    id.into(),
                    Assignment {
                        binding: Binding {
                            value,
                            ..Binding::new(ActionKind::Shortcut)
                        },
                        name: None,
                    },
                );
            }
            layer.insert(
                "KEY_3".into(),
                Assignment {
                    binding: Binding::new(ActionKind::Disabled),
                    name: None,
                },
            );
            let mut device = Config::physical_buttons(p, Some(&set), &[]).unwrap();
            assert!(device.requires_physical_buttons());
            assert!(device.uses(30) && device.uses(46) && !device.uses(32));
            assert_eq!(device.uses(Button::Right as u8), pid == DOCK);
            assert!(device.live_buttons.is_none() && device.live_dpi.is_none());
            assert_eq!(device.skipped().len(), 1);
            assert!(device.approval(&Game::new_link()).is_err());
            let mut after = device.clone();
            device
                .bind_input(pid, Unit::new(pid, b"USB", 4), None)
                .unwrap();
            after
                .bind_input(pid, Unit::new(pid, b"USB", 5), None)
                .unwrap();
            assert_ne!(device, after);
            assert!(Config::default().with_mouse(device).is_err());
            let regular = Config::reviewed(p, Some(&set), &[]).unwrap();
            assert!(!regular.uses(30) && !regular.uses(46) && !regular.uses(32));
            assert_eq!(regular.uses(Button::Right as u8), pid == WIRED);
            for linked in [
                Config::linked(p, &set, &[], Default::default()),
                Config::shortcut(p, &set, &[], Default::default()),
            ] {
                if pid == DOCK {
                    assert!(linked.is_err());
                } else {
                    let cfg = linked.unwrap();
                    assert!(cfg.uses(Button::Right as u8));
                    assert!(!cfg.uses(30) && !cfg.uses(46) && !cfg.uses(32));
                    assert_eq!(cfg.skipped().len(), 3);
                }
            }
        }
        for pid in [0x21, 0x31, 0x41, 0x50, 0x53] {
            assert!(
                Config::physical_buttons(&PRODUCTS[&pid], Some(&Profiles::default()), &[]).is_err()
            );
        }
    }

    #[test]
    fn old_pointer_profiles_never_gain_mouse_button_sessions_by_inheritance() -> anyhow::Result<()>
    {
        use crate::game_keys::mouse_ports;
        for p in PRODUCTS.values().filter(|p| mouse_ports::model(p)) {
            let bind = |value| Assignment {
                binding: Binding {
                    value,
                    ..Binding::new(ActionKind::Shortcut)
                },
                name: None,
            };
            let mut set = Profiles::default();
            if !mouse_ports::dock(p.pid) {
                set.entries.get_mut("Default").unwrap()[0].insert("Button4".into(), bind(12));
            }
            let before = Config::reviewed(p, Some(&set), &[])?;
            assert!(Config::physical_buttons(p, Some(&set), &[])?.empty());
            let layer = &mut set.entries.get_mut("Default").unwrap()[0];
            for b in &p.layout().buttons {
                if b.editable(p) && mouse_ports::physical_only(p, b) {
                    layer.insert(b.id.clone(), bind(9));
                }
            }
            let regular = Config::reviewed(p, Some(&set), &[])?;
            assert_eq!(regular, before);
            let manual = Config::physical_buttons(p, Some(&set), &[])?;
            assert!(!manual.empty());
            assert!(
                manual
                    .sources()
                    .all(|u| !regular.uses(*u) && mouse_ports::eligible(p.pid, *u))
            );
            for attempt in [
                Config::linked(p, &set, &[], Default::default()),
                Config::shortcut(p, &set, &[], Default::default()),
            ] {
                if mouse_ports::dock(p.pid) {
                    assert!(attempt.is_err());
                } else {
                    let linked = attempt?;
                    assert_eq!(linked.assigned(), before.assigned());
                    assert!(linked.uses(Button::Back as u8));
                    assert!(manual.sources().all(|u| !linked.uses(*u)));
                }
            }
        }
        Ok(())
    }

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
                if !assignments::available(p, b)
                    || crate::game_keys::mouse_ports::physical_only(p, b)
                {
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
            if crate::game_keys::mouse_ports::dock(p.pid) {
                assert_eq!(n, 0);
                assert!(Config::reviewed(p, Some(&set), &[]).unwrap().empty());
                continue;
            }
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
