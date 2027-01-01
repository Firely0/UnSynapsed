//! Original switch outputs keyed by canonical model, layout ID and layer.
//! The reset command only stages an assignment. All normal route, inventory,
//! slot and write checks still run before saving to a device.
use super::{Assignment, BTreeMap, LazyLock, Product};
use crate::{
    bindings::{ActionKind, Binding, input},
    catalog::{PRODUCTS, buttons, onboard::MODELS},
    model::naga_v3_pro::WIRED,
};

#[derive(Clone, Copy)]
pub struct Menu {
    names: &'static str,
    pub locked: bool,
}
impl Menu {
    pub fn position(self, name: &str) -> usize {
        self.names
            .split(',')
            .position(|n| n == name || n == "CONTROLLER_V2" && name == "CONTROLLER")
            .unwrap_or(usize::MAX)
    }
    pub fn has(self, name: &str) -> bool {
        self.names.split(',').any(|n| n == name)
    }
    pub fn fixed(self) -> bool {
        self.names.is_empty()
    }
    pub fn offers(self, kind: ActionKind) -> bool {
        use ActionKind::*;
        match kind {
            Disabled => self.has("DISABLE"),
            Mouse | DoubleClick | TurboMouse | WheelMode => self.has("MOUSE_FUNCTION"),
            Shortcut | TurboKey => self.has("KEYBOARD_FUNCTION"),
            MacroRepeat | MacroHeld | MacroToggle | MacroQueue => self.has("MACRO"),
            Dpi | DpiStage | DpiClutch => self.has("SENSITIVITY"),
            ScrollStage => self.has("SCROLLING"),
            Profile | ProfileSlot => self.has("SWITCH_PROFILE"),
            HyperShift => self.has("RAZER_HYPERSHIFT"),
            Media => self.has("MULTIMEDIA"),
            Controller => self.has("CONTROLLER_V2") || self.has("CONTROLLER"),
            Perfect180 => self.has("PERFECT_180"),
            LocalKeymap => self.has("SWITCH_KEYMAP"),
            NativeDefault | SavedSetting => self.has("DEFAULT"),
        }
    }
}
struct Entry {
    actions: [Option<Binding>; 2],
    menu: Menu,
}
type Outputs = BTreeMap<&'static str, Entry>;
static ORIGINAL: LazyLock<BTreeMap<u16, Outputs>> = LazyLock::new(|| {
    let mut table = BTreeMap::new();
    let mut models = Vec::new();
    let mut lists = BTreeMap::new();
    let mut names = "";
    for line in include_str!("../../../../devices/defaults.tsv")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        if let Some(menu) = line.strip_prefix('@') {
            let (index, value) = menu.split_once('\t').expect("Invalid action category");
            assert!(
                lists
                    .insert(index, if value == "-" { "" } else { value })
                    .is_none()
            );
            continue;
        }
        if let Some((ids, index)) = line.strip_prefix('[').and_then(|s| s.split_once("]\t")) {
            names = lists[index];
            models = ids
                .split(',')
                .map(|id| u16::from_str_radix(id, 16).expect("Invalid default model"))
                .collect();
            continue;
        }
        let locked = line.ends_with("\t!");
        let [key, standard, shifted]: [&str; 3] = line
            .strip_suffix("\t!")
            .unwrap_or(line)
            .split('\t')
            .collect::<Vec<_>>()
            .try_into()
            .expect("Invalid default output row");
        let modes = [standard, shifted].map(|s| {
            if s == "-" {
                None
            } else {
                Some(parse(s).unwrap_or_else(|| panic!("Invalid default for {key}: {s}")))
            }
        });
        assert!(!models.is_empty());
        for &model in &models {
            assert!(
                table
                    .entry(model)
                    .or_insert_with(Outputs::new)
                    .insert(
                        key,
                        Entry {
                            actions: modes.clone(),
                            menu: Menu { names, locked }
                        }
                    )
                    .is_none(),
                "Duplicate default {model} {key}"
            );
        }
    }
    table
});

fn parse(token: &str) -> Option<Binding> {
    use ActionKind::*;
    let simple = |kind, value| Binding {
        value,
        ..Binding::new(kind)
    };
    let assignment = match token.split('/').collect::<Vec<_>>().as_slice() {
        ["off"] => Binding::new(Disabled),
        ["shift"] => Binding::new(HyperShift),
        ["wheel"] => Binding::new(WheelMode),
        ["mouse", v] => simple(Mouse, v.parse().ok()?),
        ["mouse", v, hz] => Binding {
            count: hz.parse().ok()?,
            ..simple(TurboMouse, v.parse().ok()?)
        },
        ["key", v] => simple(Shortcut, v.parse().ok()?),
        ["key", v, mods] => Binding {
            mods: mods.parse().ok()?,
            ..simple(Shortcut, v.parse().ok()?)
        },
        ["alias", v, mods] => Binding {
            mods: mods.parse().ok()?,
            ..simple(
                Shortcut,
                crate::bindings::keycodes::keyboard_usage(v).ok()?.into(),
            )
        },
        ["special", v] => simple(NativeDefault, u16::from_str_radix(v, 16).ok()?),
        ["dpi", v] => simple(Dpi, v.parse().ok()?),
        ["stage", v] => simple(ScrollStage, v.parse().ok()?),
        ["clutch", v] => simple(DpiClutch, v.parse().ok()?),
        ["profile", v] => simple(Profile, v.parse().ok()?),
        ["pad", v] => simple(Controller, v.parse().ok()?),
        ["media", v] => simple(Media, v.parse().ok()?),
        _ => return None,
    };
    assignment.encode().ok()?;
    Some(assignment)
}

// Only the three original BlackWidow aliases have their own established
// function layer. For other templates, the local Hypershift layer starts
// from the ordinary desktop event, without the donor's Fn commands.
fn keyboard_template(model: u16) -> Option<(u16, bool)> {
    let layout = super::legacy_keyboard_layout(model)?;
    // Portable boards borrow the geometry of later Blades. The physical
    // key list is checked by legacy::includes before this lookup.
    let keys = if super::portable::template(model).is_some() {
        0x0216
    } else {
        layout
    };
    Some((keys, matches!(model, 0x011a..=0x011c)))
}

pub fn binding(model: u16, id: &str, shift: bool) -> Option<Binding> {
    if !super::legacy::includes(model, id) {
        return None;
    }
    if let Some(usage) = crate::game_keys::mouse_ports::number(model, id) {
        return Some(Binding {
            value: u16::from(usage),
            ..Binding::new(ActionKind::Shortcut)
        });
    }
    if let Some(value) = super::legacy::mouse_button(model, id) {
        return Some(Binding {
            value,
            ..Binding::new(ActionKind::Mouse)
        });
    }
    let (source, native) = keyboard_template(model).unwrap_or((model, true));
    let action = ORIGINAL.get(&source)?.get(id)?.actions[usize::from(shift && native)].as_ref()?;
    (native
        || matches!(
            action.kind,
            ActionKind::Shortcut | ActionKind::Mouse | ActionKind::Disabled
        ))
    .then(|| action.clone())
}

pub(crate) fn has_category(model: u16, key: &str) -> bool {
    ORIGINAL
        .get(&model)
        .is_some_and(|items| items.values().any(|e| e.menu.has(key)))
}
pub fn menu(model: u16, id: &str) -> Option<Menu> {
    if !super::legacy::includes(model, id) {
        return None;
    }
    if crate::game_keys::mouse_ports::number(model, id).is_some()
        || crate::game_keys::mouse_ports::tilt_input(model, id)
        || (crate::game_keys::mouse_ports::dock(model)
            && !crate::game_keys::mouse_ports::dock_wheel(model, id)
            && super::legacy::mouse_button(model, id).is_some())
    {
        // An additional action cannot suppress the original desktop event.
        return Some(Menu {
            names: "DEFAULT,KEYBOARD_FUNCTION,MOUSE_FUNCTION,MACRO,RAZER_HYPERSHIFT,MULTIMEDIA",
            locked: false,
        });
    }
    let locked = if let Some((layout, native)) = keyboard_template(model) {
        Some(ORIGINAL.get(&layout)?.get(id)?.menu.locked && native)
    } else {
        super::legacy::mouse_button(model, id).map(|_| false)
    };
    if let Some(locked) = locked {
        // Only offer actions the local player can execute.
        return Some(Menu {
            names: if super::keymaps::desktop(model) {
                "DEFAULT,KEYBOARD_FUNCTION,MOUSE_FUNCTION,SWITCH_KEYMAP,MACRO,RAZER_HYPERSHIFT,MULTIMEDIA,DISABLE"
            } else {
                "DEFAULT,KEYBOARD_FUNCTION,MOUSE_FUNCTION,MACRO,RAZER_HYPERSHIFT,MULTIMEDIA,DISABLE"
            },
            locked,
        });
    }
    Some(ORIGINAL.get(&model)?.get(id)?.menu)
}
pub fn assignment(p: &Product, id: &str, shift: bool) -> Option<Assignment> {
    let binding = binding(p.model, id, shift)?;
    allows_extra(p, id, shift, &binding).then_some(Assignment {
        binding,
        name: None,
    })
}
pub fn is_original(p: &Product, id: &str, shift: bool, a: &Assignment) -> bool {
    a.name.is_none()
        && binding(p.model, id, shift)
            .is_some_and(|expected| expected.encode().ok() == a.binding.encode().ok())
}

/// The dedicated editor addresses switches by number, including plate and layer.
fn mouse_id(key: u16) -> Option<&'static str> {
    let p = PRODUCTS.get(&WIRED)?;
    p.layout()
        .buttons
        .iter()
        .find(|b| buttons::mouse_id(p, &b.input, &b.view) == Some(key as u8))
        .map(|b| b.id.as_str())
}
pub fn mouse_menu(key: u16) -> Option<Menu> {
    menu(WIRED, mouse_id(key)?)
}
pub fn mouse(key: u16) -> Option<Binding> {
    binding(WIRED, mouse_id(key)?, key >= 256)
}

pub fn stage_options(p: &Product) -> Vec<(u16, &'static str)> {
    let Some(s) = MODELS.get(&p.model) else {
        return vec![];
    };
    input::SCROLL
        .iter()
        .copied()
        .filter(|&(id, _)| {
            s.feature(match id {
                2 => "SCROLL_Up",
                3 => "SCROLL_Down",
                4 => "SCROLL_CycleUp",
                _ => "SCROLL_CycleDown",
            })
        })
        .collect()
}

pub fn controller_name(p: &Product, v: u16) -> Option<&'static str> {
    // The keypad profile engine writes a single controller code. Curves and
    // extra keyboard output stay in the local switch-travel editor.
    if p.pid == crate::catalog::onboard::joystick::PID {
        return match v {
            32..=41 | 44..=47 | 52 | 53 | 128..=135
                if crate::catalog::onboard::spec(p.pid)
                    .is_some_and(|s| s.feature("controllerGroup")) =>
            {
                input::controller_name(v, false)
            }
            _ => None,
        };
    }
    if p.family != "Gamepad"
        || !MODELS
            .get(&p.model)
            .is_some_and(|s| s.feature("controllerGroup"))
    {
        return None;
    }
    let ps = matches!(p.model, 0x1025 | 0x1030);
    if (16..=21).contains(&v)
        && !p
            .layout()
            .buttons
            .iter()
            .any(|b| b.input == format!("BUTTON_M{}", v - 15))
    {
        return None;
    }
    input::controller_name(v, ps)
}

pub fn has_wheel_mode(p: &Product) -> bool {
    p.family == "Mouse" && p.layout().buttons.iter().any(|b| b.input == "DKM_M_106")
}

/// Never allow an imported/device-only action to choose an arbitrary system
/// function. A special key can only restore its own captured factory output.
pub fn allows_extra(p: &Product, id: &str, shift: bool, a: &Binding) -> bool {
    match a.kind {
        ActionKind::NativeDefault => {
            matches!(p.family, "Keyboard" | "Keypad" | "Laptop")
                && binding(p.model, id, shift).as_ref() == Some(a)
        }
        // On the V2 Pro only the digital stick uses local map switching.
        // Its native analog keys keep the device's own Hypershift support.
        ActionKind::HyperShift if matches!(p.model, 0x22b | 0x244) => {
            !shift
                && p.layout()
                    .buttons
                    .iter()
                    .find(|b| b.id == id)
                    .and_then(|b| crate::catalog::onboard::inputs::route(p, b))
                    .is_some_and(|r| r.local_layers(p.model) && !r.pulse())
        }
        ActionKind::Perfect180 => crate::catalog::turn::eligible(p, id, shift),
        ActionKind::Controller => {
            controller_name(p, a.value).is_some()
                && (p.family == "Gamepad"
                    || (menu(p.model, id).is_some_and(|m| m.offers(a.kind))
                        && a.mods == 0
                        && a.count == 1))
        }
        ActionKind::ScrollStage => stage_options(p).iter().any(|&(v, _)| a.value == v),
        ActionKind::WheelMode => has_wheel_mode(p),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_layer_and_encoding_match() {
        let mut tested = 0;
        for (&model, keys) in ORIGINAL.iter() {
            let p = &PRODUCTS[&model];
            assert_eq!(model, p.model);
            for (&key, entry) in keys {
                let modes = &entry.actions;
                assert!(
                    p.layout()
                        .buttons
                        .iter()
                        .any(|b| b.id == key && b.editable(p)),
                    "{model} {key}"
                );
                for (layer, a) in modes.iter().enumerate() {
                    let Some(a) = a else { continue };
                    let report = a.encode().unwrap();
                    assert_eq!(
                        Binding::from_report(&report).as_ref(),
                        Some(a),
                        "{model} {key}"
                    );
                    assert!(
                        allows_extra(p, key, layer == 1, a),
                        "{model} {key} {layer} {a:?}"
                    );
                    if a.kind == ActionKind::NativeDefault {
                        assert!(!allows_extra(p, "KEY_A", layer == 1, a));
                    }
                    tested += 1;
                }
            }
        }
        assert!(tested >= 20_000);
    }
    #[test]
    fn physical_keys_and_layer_restrictions() {
        for p in PRODUCTS.values().filter(|p| p.variant == "Main") {
            for key in p.layout().buttons.iter().filter(|b| b.editable(p)) {
                let list = menu(p.model, &key.id)
                    .unwrap_or_else(|| panic!("Missing actions on {} {}", p.model, key.id));
                assert!(!list.has("AI_LAUNCHER"));
                if list.locked {
                    assert!(!key.layer_editable(p, true));
                }
            }
        }
        assert!(!mouse_menu(9).unwrap().offers(ActionKind::HyperShift));
        assert!(mouse_menu(9).unwrap().offers(ActionKind::MacroHeld));
        assert!(
            menu(0xa7, "DKM_SB_08")
                .unwrap()
                .offers(ActionKind::ScrollStage)
        );
    }
    #[test]
    fn mouse_default_follows_switch_and_plate() {
        assert_eq!(mouse(128).unwrap().kind, ActionKind::Disabled);
        assert_eq!(mouse(14).unwrap().kind, ActionKind::Profile);
        assert_eq!(mouse(57).unwrap().kind, ActionKind::HyperShift);
        for start in [64, 80, 64 + 256, 80 + 256] {
            assert_eq!(mouse(start).unwrap().value, 30);
            assert_eq!(mouse(start + 5).unwrap().value, 35);
        }
        assert!(mouse(1).is_none());
        assert_eq!(mouse(52).unwrap().count, 50);
    }
}
