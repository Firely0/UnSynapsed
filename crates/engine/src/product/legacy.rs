//! Standard desktop inputs documented in docs/legacy-usb.md. These are
//! logical actions from the OS, not physical switch IDs or USB commands.
use super::{Input, LAYOUTS, Layout, LazyLock};

// Keep the primary click visible and protected. Never infer a physical
// switch address, a tilt direction or a side button from the product name.
const BUTTONS: [(&str, &str, u16); 9] = [
    ("LeftClick", "Left click", 1),
    ("RightClick", "Right click", 2),
    ("ScrollButton", "Scroll click", 3),
    // Keep these before the wheel directions. The UI numbers positions
    // in order while Back and Forward always retain labels 4 and 5.
    ("Button4", "Mouse button 4", 4),
    ("Button5", "Mouse button 5", 5),
    ("ScrollUp", "Scroll up", 9),
    ("ScrollDown", "Scroll down", 10),
    ("ScrollLeft", "Tilt left", 104),
    ("ScrollRight", "Tilt right", 105),
];

#[derive(Clone, Copy)]
enum Mouse {
    Wheel,
    Navigation,
    Tilt,
    Thumb,
    TiltThumb,
    Hex,
}

impl Mouse {
    fn inputs(self) -> impl Iterator<Item = (&'static str, &'static str, u16)> {
        BUTTONS.into_iter().filter(move |&(_, _, code)| match code {
            4 | 5 => !matches!(self, Self::Wheel),
            104 | 105 => matches!(self, Self::TiltThumb | Self::Tilt),
            _ => true,
        })
    }
}

fn pointer(model: u16) -> Option<Mouse> {
    if let Some(pad) = crate::game_keys::mouse_ports::thumb(model) {
        return match pad.buttons {
            6 => Some(Mouse::Hex),
            12 if crate::game_keys::mouse_ports::tilt(model) => Some(Mouse::TiltThumb),
            12 => Some(Mouse::Thumb),
            _ => None,
        };
    }
    match model {
        0x0001 | 0x0002 | 0x0003 | 0x0009 | 0x0012 | 0x001c | 0x0020 | 0x0032 | 0x0035 | 0x0038
        | 0x003c | 0x0041 | 0x0042 | 0x004e | 0x004f | 0x0054 | 0x005b | 0x005e => {
            Some(Mouse::Wheel)
        }
        0x0005 | 0x0007 | 0x000a | 0x000c | 0x000d | 0x0013 | 0x0016 | 0x0017 | 0x001a | 0x001e
        | 0x0022 | 0x0024 | 0x0029 | 0x002a | 0x002f | 0x0034 | 0x0037 | 0x0039 | 0x0043
        | 0x0048 | 0x004c | 0x004d | 0x005f | 0x0101 => Some(Mouse::Navigation),
        pid if crate::game_keys::mouse_ports::tilt(pid) => Some(Mouse::Tilt),
        pid if crate::game_keys::mouse_ports::dock(pid) => Some(Mouse::Navigation),
        _ => None,
    }
}

pub(crate) fn mouse(model: u16) -> bool {
    pointer(model).is_some()
}

pub(super) fn mouse_button(model: u16, id: &str) -> Option<u16> {
    pointer(model)?
        .inputs()
        .find_map(|(input, _, value)| (input == id && value != 1).then_some(value))
}

fn pointer_layout(mouse: Mouse) -> Layout {
    let mut buttons: Vec<_> = mouse
        .inputs()
        .map(|(id, label, code)| Input {
            id: id.into(),
            input: id.into(),
            label: label.into(),
            side: if matches!(code, 1 | 3 | 4 | 5 | 104) {
                "left"
            } else {
                "right"
            }
            .into(),
            enabled: code != 1,
            view: "Top view".into(),
            x: None,
            y: None,
            w: None,
            h: None,
        })
        .collect();
    if matches!(mouse, Mouse::Thumb | Mouse::TiltThumb | Mouse::Hex) {
        // Reuse only the ordinary number-row legends, never a later
        // Naga's switch addresses or a different thumb layout.
        let count = if matches!(mouse, Mouse::Hex) { 6 } else { 12 };
        for (i, &(id, ..)) in crate::catalog::onboard::keypad::NUMBERS[..count]
            .iter()
            .enumerate()
        {
            buttons.push(Input {
                id: id.into(),
                input: id.into(),
                label: format!("Side button {}", i + 1),
                side: match mouse {
                    // The illustrated plate has six callouts per side.
                    Mouse::TiltThumb if i >= 6 => "right",
                    Mouse::TiltThumb => "left",
                    _ if i % 3 == 2 => "right",
                    _ => "left",
                }
                .into(),
                enabled: true,
                view: crate::game_keys::mouse_ports::SIDE.into(),
                x: None,
                y: None,
                w: None,
                h: None,
            });
        }
    }
    Layout {
        tabs: vec!["Customize".into()],
        buttons,
    }
}

// The Marauder combines the navigation and number pads. SWTOR has
// special switches in place of Print Screen, Scroll Lock and Pause.
pub(super) fn includes(model: u16, id: &str) -> bool {
    if let Some(layout) = super::portable::layout(model) {
        return layout.buttons.iter().any(|b| b.id == id && b.enabled);
    }
    match model {
        0x0019
            if matches!(
                id,
                "KEY_INSERT"
                    | "KEY_HOME"
                    | "KEY_PAGE_UP"
                    | "KEY_DELETE"
                    | "KEY_END"
                    | "KEY_PAGE_DOWN"
            ) || id.ends_with("_ARROW") =>
        {
            false
        }
        0x0019 | 0x002b => !matches!(id, "KEY_PRINT_SCREEN" | "KEY_SCROLL_LOCK" | "KEY_PAUSE"),
        0x0102 | 0x0105 | 0x0106 => !matches!(
            id,
            "KEY_FN" | "KEY_PRINT_SCREEN" | "KEY_SCROLL_LOCK" | "KEY_PAUSEE"
        ),
        _ => true,
    }
}

fn compact(model: u16) -> Layout {
    let mut buttons = LAYOUTS[&0x0209].buttons.clone();
    buttons.retain(|k| includes(model, &k.id));
    if model == 0x0019 {
        // Center the main block after dropping the combined side pad.
        let right = buttons
            .iter()
            .filter_map(|k| Some(k.x? + k.w? / 2.))
            .fold(0., f32::max);
        for b in &mut buttons {
            b.x = b.x.map(|x| x + (1. - right) / 2.);
        }
    }
    Layout {
        tabs: vec!["Customize".into()],
        buttons,
    }
}

// Tarantula and the original ProType have a two-column navigation
// block with a tall Delete key and Insert above the number pad.
fn vertical_navigation() -> Layout {
    let template = &LAYOUTS[&0x0216].buttons;
    let slot = |id: &str| template.iter().find(|k| k.id == id).unwrap();
    let mut buttons = template.clone();
    buttons.retain(|k| includes(0x0102, &k.id));
    for key in &mut buttons {
        let (column, row) = match key.id.as_str() {
            "KEY_INSERT" => ("KEY_NUMPAD_NUM_LOCK", "KEY_PRINT_SCREEN"),
            "KEY_HOME" => ("KEY_INSERT", "KEY_HOME"),
            "KEY_END" => ("KEY_HOME", "KEY_HOME"),
            "KEY_DELETE" => ("KEY_INSERT", "KEY_NUMPAD_PLUS"),
            "KEY_PAGE_UP" => ("KEY_HOME", "KEY_NUMPAD_7"),
            "KEY_PAGE_DOWN" => ("KEY_HOME", "KEY_NUMPAD_4"),
            "KEY_APPLICATION" => ("KEY_FN", "KEY_APPLICATION"),
            "KEY_RIGHT_CTRL" => ("KEY_APPLICATION", "KEY_RIGHT_CTRL"),
            "KEY_LEFT_ARROW" => ("KEY_F12", "KEY_LEFT_ARROW"),
            "KEY_DOWN_ARROW" => ("KEY_LEFT_ARROW", "KEY_DOWN_ARROW"),
            "KEY_UP_ARROW" => ("KEY_LEFT_ARROW", "KEY_UP_ARROW"),
            "KEY_RIGHT_ARROW" => ("KEY_DOWN_ARROW", "KEY_RIGHT_ARROW"),
            _ => continue,
        };
        let (x, y) = (slot(column), slot(row));
        (key.x, key.w, key.y, key.h) = (x.x, x.w, y.y, y.h);
    }
    Layout {
        tabs: vec!["Customize".into()],
        buttons,
    }
}

pub(super) fn layout(model: u16) -> Option<&'static Layout> {
    if let Some(layout) = super::portable::layout(model) {
        return Some(layout);
    }
    static WHEEL: LazyLock<Layout> = LazyLock::new(|| pointer_layout(Mouse::Wheel));
    static NAVIGATION: LazyLock<Layout> = LazyLock::new(|| pointer_layout(Mouse::Navigation));
    static TILT: LazyLock<Layout> = LazyLock::new(|| pointer_layout(Mouse::Tilt));
    static THUMB: LazyLock<Layout> = LazyLock::new(|| pointer_layout(Mouse::Thumb));
    static TILT_THUMB: LazyLock<Layout> = LazyLock::new(|| pointer_layout(Mouse::TiltThumb));
    static HEX: LazyLock<Layout> = LazyLock::new(|| pointer_layout(Mouse::Hex));
    static CLASSIC: LazyLock<Layout> = LazyLock::new(|| {
        let mut buttons = LAYOUTS[&0x0216].buttons.clone();
        // These boards have a second Windows key in the locked Fn position.
        if let Some(key) = buttons.iter_mut().find(|k| k.id == "KEY_FN") {
            key.label = "Windows".into();
            key.enabled = false;
        }
        Layout {
            tabs: vec!["Customize".into()],
            buttons,
        }
    });
    static VERTICAL: LazyLock<Layout> = LazyLock::new(vertical_navigation);
    static MARAUDER: LazyLock<Layout> = LazyLock::new(|| compact(0x0019));
    static SWTOR: LazyLock<Layout> = LazyLock::new(|| compact(0x002b));
    static TRON: LazyLock<Layout> = LazyLock::new(|| {
        // Use the fixed keyboard only. Fn is next to Space, then Alt.
        // The detachable number pad can be on either side or absent.
        let mut board = compact(0x0023);
        let b = &mut board.buttons;
        let index = |id: &str| b.iter().position(|key| key.id == id).unwrap();
        let (alt, function) = (index("KEY_RIGHT_ALT"), index("KEY_FN"));
        let (x, w) = (b[alt].x, b[alt].w);
        (b[alt].x, b[alt].w) = (b[function].x, b[function].w);
        (b[function].x, b[function].w) = (x, w);
        board
    });
    match model {
        0x0102 | 0x0105 | 0x0106 => Some(&VERTICAL),
        0x0109 | 0x010b | 0x0200 => Some(&CLASSIC),
        0x0019 => Some(&MARAUDER),
        0x0023 => Some(&TRON),
        0x002b => Some(&SWTOR),
        _ => Some(match pointer(model)? {
            Mouse::Wheel => &WHEEL,
            Mouse::Navigation => &NAVIGATION,
            Mouse::Tilt => &TILT,
            Mouse::Thumb => &THUMB,
            Mouse::TiltThumb => &TILT_THUMB,
            Mouse::Hex => &HEX,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{PRODUCTS, buttons, onboard},
        game_keys::{assignments, pointer::Button},
        product::defaults,
    };

    #[test]
    fn classic_usb_inputs_are_local_only_and_docks_are_not_sources() {
        for pid in [
            0x0001, 0x0002, 0x0003, 0x0005, 0x0007, 0x0009, 0x000a, 0x000c, 0x000d, 0x000f, 0x0012,
            0x0017, 0x0019, 0x001a, 0x001c, 0x001e, 0x0021, 0x0022, 0x0023, 0x002a, 0x002b, 0x0031,
            0x0033, 0x0035, 0x003c, 0x004a, 0x004b, 0x004d, 0x004e, 0x0101, 0x0102, 0x0105, 0x0106,
            0x0109, 0x010b, 0x0110, 0x0119, 0x011f, 0x0200, 0x020d, 0x020e, 0x0218, 0x0219, 0x021b,
        ] {
            let p = &PRODUCTS[&pid];
            assert_eq!((p.model, p.variant), (pid, "Other"));
            assert!(p.controls.is_empty() && p.separate_actions().is_empty());
            assert!(!p.has_hardware() && !p.can_write() && !p.dedicated());
            assert!(onboard::spec(pid).is_none() && !onboard::MODELS.contains_key(&pid));
            assert!(!crate::catalog::switchblade::supported(pid));
            #[cfg(target_os = "linux")]
            assert!(crate::catalog::units::access::commands(pid).is_none());
            if matches!(
                pid,
                0x000f | 0x0021 | 0x0031 | 0x0033 | 0x004a | 0x004b | 0x0218
            ) {
                assert_eq!(p.support(), "Identification only");
                assert!(!p.can_assign() && !assignments::supported(p));
                assert!(!assignments::linkable(p, false) && !assignments::linkable(p, true));
                continue;
            }
            let pointer = p.family == "Mouse";
            assert_eq!(p.support(), "Local assignments only");
            assert_eq!(p.tabs(), ["Customize", "Overview"]);
            assert!(assignments::supported(p) && assignments::linkable(p, pointer));
            assert!(!assignments::linkable(p, !pointer));
            for key in &p.layout().buttons {
                assert!(buttons::stored_address(p, key).is_none());
                assert!(buttons::physical(p, &key.input, &key.view).is_none());
                assert_eq!(key.editable(p), assignments::available(p, key));
                if key.editable(p) {
                    assert!(key.accepts_macro(p, false));
                    assert!(assignments::legacy_macro_key(pid, &key.id).is_none());
                    if pointer {
                        let base = defaults::binding(pid, &key.id, false).unwrap();
                        assert_eq!(Button::from_code(base.value), Button::from_input(key));
                    }
                }
            }
        }
    }

    #[test]
    fn desktop_key_templates_cannot_enable_firmware_recording() {
        use crate::catalog::onboard::local::record_switch;
        for p in PRODUCTS.values().filter(|p| {
            crate::product::legacy_keyboard_layout(p.model).is_some()
                && !matches!(p.model, 0x011a..=0x011c)
        }) {
            assert!(record_switch::key(p).is_none(), "{:04X}", p.pid);
            for key in &p.layout().buttons {
                let standard = defaults::binding(p.model, &key.id, false);
                assert_eq!(standard, defaults::binding(p.model, &key.id, true));
                assert!(
                    standard.is_none_or(|a| a.kind != crate::bindings::ActionKind::NativeDefault)
                );
                if key.editable(p) {
                    assert!(
                        !defaults::menu(p.model, &key.id).unwrap().locked,
                        "{:04X} {}",
                        p.pid,
                        key.id
                    );
                }
            }
        }
        for pid in [0x011a, 0x011b, 0x011c] {
            assert_eq!(record_switch::key(&PRODUCTS[&pid]).unwrap().name, "Fn + F9");
            assert!(defaults::menu(pid, "KEY_F9").unwrap().locked);
        }
        let key = defaults::binding(0x011a, "KEY_F9", true).unwrap();
        assert!(!defaults::allows_extra(
            &PRODUCTS[&0x0019],
            "KEY_F9",
            true,
            &key
        ));
    }

    #[test]
    fn standard_mappings_keep_their_own_controls_and_leave_docks_alone() {
        for pid in [0x0025, 0x003f, 0x0045] {
            let p = &PRODUCTS[&pid];
            assert!(mouse(pid) && !assignments::linkable(p, true));
            assert!(
                p.layout()
                    .buttons
                    .iter()
                    .all(|b| crate::game_keys::mouse_ports::physical_only(p, b))
            );
            assert!(p.has_hardware());
        }
        for pid in [
            0x0013, 0x0015, 0x0016, 0x001f, 0x0020, 0x0024, 0x0029, 0x002e, 0x002f, 0x0032, 0x0034,
            0x0036, 0x0037, 0x0038, 0x0039, 0x003e, 0x0040, 0x0041, 0x0042, 0x0043, 0x0044, 0x0048,
            0x004c, 0x004f, 0x0054, 0x005b, 0x005e, 0x005f, 0x010d, 0x010e, 0x010f, 0x0118, 0x0202,
            0x0204, 0x0214, 0x0217, 0x021a, 0x021f,
        ] {
            let p = &PRODUCTS[&pid];
            let pointer = p.family == "Mouse";
            assert!(
                p.can_assign() && assignments::linkable(p, pointer),
                "{pid:04X}"
            );
            assert!(!p.dedicated() && !p.bluetooth && onboard::spec(pid).is_none());
            assert!(p.tabs().contains(&"Customize"));
            if p.controls.is_empty() {
                assert_eq!(p.support(), "Local assignments only");
                assert!(!p.has_hardware());
            } else {
                assert!(p.has_hardware());
                assert!(p.support().contains("Local macros"));
                for control in &p.controls {
                    assert!(p.tabs().contains(&control.tab_for(pid)), "{pid:04X}");
                }
            }
            if !pointer {
                let keys = if pid == 0x021a { 87 } else { 104 };
                assert_eq!(p.layout().buttons.len(), keys);
                assert!(
                    p.layout()
                        .buttons
                        .iter()
                        .all(|key| !key.id.starts_with("DKM_"))
                );
            }
            for key in &p.layout().buttons {
                assert!(buttons::physical(p, &key.input, &key.view).is_none());
                assert!(buttons::stored_address(p, key).is_none());
                assert_eq!(key.editable(p), assignments::available(p, key));
                assert!(assignments::legacy_macro_key(p.model, &key.id).is_none());
            }
        }
    }

    #[test]
    fn local_templates_omit_unverified_inputs_and_do_not_expand_by_name() {
        // Reclusa's internal USB hub must not become a second keyboard.
        assert!(!PRODUCTS.contains_key(&0x0103));
        for pid in [0x0102, 0x0105, 0x0106] {
            let keys = &PRODUCTS[&pid].layout().buttons;
            let get = |id: &str| keys.iter().find(|k| k.id == id).unwrap();
            assert_eq!(get("KEY_INSERT").x, get("KEY_NUMPAD_NUM_LOCK").x);
            assert!(get("KEY_INSERT").y < get("KEY_NUMPAD_NUM_LOCK").y);
            assert_eq!(get("KEY_DELETE").h, get("KEY_NUMPAD_PLUS").h);
            assert_eq!(get("KEY_HOME").x, get("KEY_DELETE").x);
            assert_eq!(get("KEY_END").x, get("KEY_PAGE_UP").x);
            assert_eq!(get("KEY_PAGE_UP").x, get("KEY_PAGE_DOWN").x);
            assert!(!keys.iter().any(|k| k.id == "KEY_FN"));
        }
        for pid in [0x0109, 0x010b, 0x0200] {
            let p = &PRODUCTS[&pid];
            let w = &p.layout().buttons;
            assert_eq!(
                w.iter()
                    .filter(|b| b.label == "Windows" && !b.editable(p))
                    .count(),
                2
            );
        }
        let old_republic = &PRODUCTS[&0x002b];
        assert_eq!(old_republic.layout().buttons.len(), 84);
        for id in [
            "KEY_PRINT_SCREEN",
            "KEY_SCROLL_LOCK",
            "KEY_PAUSE",
            "DKM_M_01",
        ] {
            assert!(!old_republic.layout().buttons.iter().any(|k| k.id == id));
            assert!(defaults::menu(old_republic.model, id).is_none());
        }
        let marauder = &PRODUCTS[&0x0019];
        assert_eq!(marauder.layout().buttons.len(), 74);
        for id in ["KEY_UP_ARROW", "KEY_HOME", "KEY_NUMPAD_8"] {
            assert!(!marauder.layout().buttons.iter().any(|k| k.id == id));
            assert!(defaults::binding(marauder.model, id, false).is_none());
        }
        let tron = &PRODUCTS[&0x0023].layout().buttons;
        assert_eq!(tron.len(), 87);
        let x = |id: &str| tron.iter().find(|k| k.id == id).unwrap().x.unwrap();
        assert!(x("KEY_SPACEBAR") < x("KEY_FN") && x("KEY_FN") < x("KEY_RIGHT_ALT"));
        assert_eq!(PRODUCTS[&0x021b].layout().buttons.len(), 87);
        assert_eq!(PRODUCTS[&0x0119].layout().buttons.len(), 104);
        for pid in [
            0x0001, 0x0002, 0x0003, 0x0009, 0x0012, 0x001c, 0x0035, 0x003c, 0x004e, 0x0020, 0x0032,
            0x0038, 0x0041, 0x0042, 0x004f, 0x0054, 0x005b, 0x005e,
        ] {
            assert!(mouse_button(pid, "Button4").is_none());
        }
        for pid in [
            0x0005, 0x0007, 0x000a, 0x000c, 0x000d, 0x0017, 0x001a, 0x001e, 0x0022, 0x002a, 0x004d,
            0x0101, 0x0013, 0x0015, 0x0016, 0x001f, 0x0024, 0x0029, 0x002e, 0x002f, 0x0034, 0x0036,
            0x0037, 0x0039, 0x003e, 0x0040, 0x0043, 0x0044, 0x0048, 0x004c, 0x005f,
        ] {
            assert_eq!(mouse_button(pid, "Button4"), Some(4));
            assert_eq!(mouse_button(pid, "Button5"), Some(5));
            let keys = &PRODUCTS[&pid].layout().buttons;
            assert_eq!(keys[3].id, "Button4");
            assert_eq!(keys[4].id, "Button5");
            assert!(mouse_button(pid, "LeftClick").is_none());
            assert!(mouse_button(pid, "RepeatScrollRight").is_none());
        }
        // No automatic opt-in for the other DeathAdder variants.
        for pid in [0x004b, 0x005c, 0x006e, 0x0098] {
            assert!(!mouse(pid));
        }
    }
}
