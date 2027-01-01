//! Public USB identities and factory desktop events in docs/legacy-usb.md.
//! A dock can be present without its mouse. Never turn a thumb grid into
//! a filter over the desktop number row or inherit a sibling interface.
use super::{Product, pointer::Button};
use crate::{catalog::onboard::keypad::NUMBERS, product::Input};

pub const EPIC_WIRED: u16 = 0x003e;
pub const EPIC_DOCK: u16 = 0x003f;
pub const SIDE: &str = "Side view";

#[derive(Clone, Copy)]
pub(crate) struct Thumb {
    pub buttons: usize,
    pub interface: u8,
    pub collection: Option<u8>,
    basic_switch: bool,
}

pub(crate) fn thumb(pid: u16) -> Option<Thumb> {
    // Only the fixed thumb controls identified in the guides. The Naga
    // 2014 and Epic Chroma use opposite keyboard interface numbers.
    let (buttons, interface, collection, basic_switch) = match pid {
        0x0015 | 0x001f => (12, 1, None, true),
        0x002e => (12, 1, Some(1), true),
        0x0036 => (6, 1, Some(1), true),
        EPIC_WIRED | EPIC_DOCK => (12, 1, None, false),
        0x0040 => (12, 2, None, false),
        _ => return None,
    };
    Some(Thumb {
        buttons,
        interface,
        collection,
        basic_switch,
    })
}

/// Synapse 2's mouse interface reports tilt separately on the Naga 2014,
/// Epic Chroma and Mamba RGB. Other models keep their existing routes.
pub fn tilt(pid: u16) -> bool {
    matches!(pid, EPIC_WIRED | EPIC_DOCK | 0x0040 | 0x0044 | 0x0045)
}

pub fn tilt_input(pid: u16, id: &str) -> bool {
    tilt(pid) && matches!(id, "ScrollLeft" | "ScrollRight")
}

pub fn basic_switch(pid: u16) -> bool {
    thumb(pid).is_some_and(|pad| pad.basic_switch)
}

pub fn dock(pid: u16) -> bool {
    matches!(pid, 0x0025 | EPIC_DOCK | 0x0045)
}

/// Only these Standard inputs can be muted in a separate, manually
/// reviewed session. The per-mouse observer cannot suppress an event.
pub fn dock_wheel(pid: u16, id: &str) -> bool {
    dock(pid) && matches!(id, "ScrollUp" | "ScrollDown")
}

pub fn disabled_wheel(pid: u16, id: &str, action: &crate::product::Assignment) -> bool {
    dock_wheel(pid, id)
        && action.binding.kind == crate::bindings::ActionKind::Disabled
        && action.name.is_none()
}

pub(crate) fn supported(pid: u16) -> bool {
    dock(pid) || tilt(pid) || thumb(pid).is_some()
}

/// The Linux input node identifies the USB interface but does not expose
/// the numbered HID collection required on two of these mice.
pub fn wayland(pid: u16) -> bool {
    supported(pid) && thumb(pid).is_none_or(|pad| pad.collection.is_none())
}

pub fn model(p: &Product) -> bool {
    supported(p.pid) && p.pid == p.model && p.family == "Mouse" && !p.bluetooth
}

pub(crate) fn number(model: u16, id: &str) -> Option<u8> {
    NUMBERS[..thumb(model)?.buttons]
        .iter()
        .find_map(|&(name, key, _)| (name == id).then_some(key))
}

/// Wired pointer controls retain their existing desktop profiles. Thumb
/// switches and receiver controls require separate user authorization.
pub fn physical_only(p: &Product, b: &Input) -> bool {
    model(p) && (dock(p.pid) || tilt_input(p.pid, &b.id) || number(p.model, &b.id).is_some())
}

pub(crate) fn interface(pid: u16, usage: u8) -> Option<u8> {
    if (dock(pid) && (Button::Right as u8..=Button::Down as u8).contains(&usage))
        || (tilt(pid) && (Button::LeftTilt as u8..=Button::RightTilt as u8).contains(&usage))
    {
        return Some(0);
    }
    let pad = thumb(pid)?;
    NUMBERS[..pad.buttons]
        .iter()
        .any(|&(_, u, _)| u == usage)
        .then_some(pad.interface)
}

pub fn eligible(pid: u16, usage: u8) -> bool {
    interface(pid, usage).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bindings::{ActionKind, Binding},
        catalog::{PRODUCTS, buttons, onboard},
        game_keys::assignments,
        product::{Assignment, defaults},
    };
    use std::collections::BTreeSet;
    #[test]
    fn legacy_tilt_is_distinct_from_scrolling_and_the_thumb_grid() {
        for p in PRODUCTS.values().filter(|p| p.family == "Mouse") {
            let expected = matches!(p.pid, 0x003e..=0x0040 | 0x0044 | 0x0045);
            for (name, button, code) in [
                ("ScrollLeft", Button::LeftTilt, 104),
                ("ScrollRight", Button::RightTilt, 105),
            ] {
                let b = p.layout().buttons.iter().find(|b| b.id == name);
                assert_eq!(b.is_some(), expected, "{:04X} {name}", p.pid);
                assert_eq!(interface(p.pid, button as u8), expected.then_some(0));
                if let Some(b) = b {
                    assert_eq!(b.view, "Top view");
                    assert_eq!(assignments::usage(p, b), Some(button as u8));
                    assert!(physical_only(p, b) && !assignments::linkable_input(p, b));
                    assert_eq!(defaults::binding(p.model, name, false).unwrap().value, code);
                    let num_lock = Assignment {
                        binding: Binding {
                            value: 0x53,
                            ..Binding::new(ActionKind::Shortcut)
                        },
                        name: None,
                    };
                    assignments::validate(p, b, false, &num_lock, &[]).unwrap();
                    assert!(assignments::momentary(p, b));
                    assert!(!dock_wheel(p.pid, name));
                }
            }
        }
    }

    #[test]
    fn mouse_button_sessions_are_separate_from_other_docks_and_hardware_routes() {
        let mut supported = BTreeSet::new();
        for p in PRODUCTS.values() {
            if !model(p) {
                assert!(!p.layout().buttons.iter().any(|b| physical_only(p, b)));
                continue;
            }
            assert!(supported.insert(p.pid));
            assert!(p.tabs().contains(&"Customize"));
            assert!(assignments::mouse(p) && p.can_assign());
            assert_eq!(assignments::linkable(p, true), !dock(p.pid));
            assert!(!assignments::linkable(p, false));
            assert!(!onboard::keypad::supported(p.pid) && onboard::spec(p.pid).is_none());
            let mut seen = BTreeSet::new();
            for b in &p.layout().buttons {
                assert!(buttons::stored_address(p, b).is_none());
                assert!(buttons::physical(p, &b.input, &b.view).is_none());
                assert!(onboard::inputs::route(p, b).is_none());
                if b.input == "LeftClick" {
                    assert!(!b.editable(p) && !assignments::available(p, b));
                    continue;
                }
                assert!(b.editable(p) && b.accepts_macro(p, false));
                let key = assignments::usage(p, b).unwrap();
                assert!(seen.insert(key));
                assert_eq!(physical_only(p, b), eligible(p.pid, key));
                assert_eq!(assignments::linkable_input(p, b), !physical_only(p, b));
                let menu = defaults::menu(p.model, &b.id).unwrap();
                let wheel = matches!(b.id.as_str(), "ScrollUp" | "ScrollDown");
                let can_disable = !physical_only(p, b) || wheel;
                assert_eq!(
                    menu.offers(ActionKind::Disabled),
                    can_disable,
                    "{:04X} {}",
                    p.pid,
                    b.id
                );
                let disable = Assignment {
                    binding: Binding::new(ActionKind::Disabled),
                    name: None,
                };
                assert_eq!(
                    assignments::validate(p, b, false, &disable, &[]).is_ok(),
                    can_disable
                );
                assert_eq!(
                    assignments::validate(p, b, true, &disable, &[]).is_ok(),
                    !physical_only(p, b)
                );
            }
            let numbers = match p.pid {
                0x0025 | 0x0044 | 0x0045 => 0,
                0x0036 => 6,
                _ => 12,
            };
            let last = if matches!(p.pid, 0x003e..=0x0040 | 0x0044 | 0x0045) {
                Button::RightTilt
            } else {
                Button::Down
            };
            let row = [30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 45, 46];
            assert_eq!(
                seen,
                row[..numbers]
                    .iter()
                    .copied()
                    .chain(Button::Right as u8..=last as u8)
                    .collect()
            );
            let side = p
                .layout()
                .buttons
                .iter()
                .filter(|b| b.view == SIDE)
                .map(|b| assignments::usage(p, b).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(side, row[..numbers]);
            assert_eq!(
                basic_switch(p.pid),
                matches!(p.pid, 0x15 | 0x1f | 0x2e | 0x36)
            );
            for key in 0..=255 {
                assert_eq!(
                    eligible(p.pid, key),
                    seen.contains(&key)
                        && (dock(p.pid) || side.contains(&key) || key > Button::Down as u8)
                );
            }
        }
        assert_eq!(
            supported,
            [
                0x0015, 0x001f, 0x0025, 0x002e, 0x0036, EPIC_WIRED, EPIC_DOCK, 0x0040, 0x0044,
                0x0045
            ]
            .into()
        );
    }
}
