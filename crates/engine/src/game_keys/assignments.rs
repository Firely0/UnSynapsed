//! Local assignments for ordinary switches. Linked programs can use the
//! same outputs independently of the device editor's storage capabilities.
use super::*;
use crate::{
    bindings::{ActionKind, Sequence},
    catalog::onboard::{
        self,
        local::{desktop::assignments::Actions, supports_key},
    },
    input_mode::legacy,
    product::{Assignment, Input, defaults},
};

pub fn board(p: &Product) -> bool {
    (matches!(p.family, "Keyboard" | "Laptop" | "Keypad")
        && crate::product::legacy_keyboard_layout(p.model).is_some())
        || (matches!(p.family, "Keyboard" | "Laptop")
            && onboard::MODELS.get(&p.model).is_some_and(|s| s.slots == 0))
}
pub fn mouse(p: &Product) -> bool {
    p.family == "Mouse"
        && !p.dedicated()
        && !p.bluetooth
        && p.pid == p.model
        && (crate::product::legacy::mouse(p.model)
            || onboard::MODELS.get(&p.model).is_some_and(|s| s.slots == 0))
}
pub fn supported(p: &Product) -> bool {
    board(p) || mouse(p)
}

/// Keep this separate from available(): opting into a program link must
/// never change what Save does in the normal device editor.
pub fn linkable(p: &Product, pointer: bool) -> bool {
    (if pointer {
        p.family == "Mouse"
    } else {
        matches!(p.family, "Keyboard" | "Laptop" | "Keypad")
    }) && p.layout().buttons.iter().any(|b| linkable_input(p, b))
}

pub(crate) fn linkable_input(p: &Product, b: &Input) -> bool {
    // A dock can remain present with the mouse switched off. Its actions
    // require a manual review each session, including wheel suppression.
    if super::mouse_ports::physical_only(p, b) {
        return false;
    }
    // A numbered side plate uses temporary physical assignments. A keyboard
    // digit emitted on Bluetooth is not an independently addressable button.
    if crate::catalog::buttons::live::Plan::covers(p, b) {
        return crate::catalog::buttons::physical(p, &b.input, &b.view).is_some()
            && onboard::inputs::route(p, b).is_none()
            && b.layer_editable(p, false);
    }
    usage(p, b).is_some()
}
/// A game can use a reviewed pair without a map of programmable keys.
/// Do not make a blank profile, mouse or native pair table into a host filter.
pub fn linkable_profile(p: &Product, pointer: bool, set: &Profiles, name: &str) -> bool {
    linkable(p, pointer)
        || (!pointer
            && software_keyboard(p)
            && set
                .preferences
                .get(name)
                .is_some_and(|prefs| active_pairs(p, prefs).is_some()))
}
pub fn momentary(p: &Product, b: &Input) -> bool {
    mouse(p) && pointer::Button::from_input(b).is_some_and(|k| pointer::Button::pulse(k as u8))
}
/// HID positions, independent of the printed characters. ISO backslash
/// (100) is distinct from backslash (49) and Application (101).
pub fn ordinary_key(key: u8) -> bool {
    matches!(key,4..=40|42..=56|58..=69|73..=82|84..=100|104..=115)
}
fn keyboard_source(base: &crate::bindings::Binding) -> Option<u8> {
    let key = u8::try_from(base.value).ok()?;
    // Leave Escape, system keys, locks and modifier switches alone.
    (base.kind == ActionKind::Shortcut && base.mods == 0 && ordinary_key(key) && supports_key(key))
        .then_some(key)
}
pub fn legacy_macro_key(model: u16, id: &str) -> Option<u8> {
    // In the legacy macro-key mode only, M1–M5 send F13–F17. Their factory
    // assignments remain disabled. The Tournament board lacks this column.
    if !legacy::supports(model) {
        return None;
    }
    let &[n @ b'1'..=b'5'] = id.strip_prefix("DKM_M_0")?.as_bytes() else {
        return None;
    };
    let usage = legacy::FIRST + (n - b'1');
    supports_key(usage).then_some(usage)
}
pub(crate) fn keyboard_input(model: u16, id: &str) -> Option<u8> {
    legacy_macro_key(model, id).or_else(|| keyboard_source(&defaults::binding(model, id, false)?))
}
pub fn usage(p: &Product, b: &Input) -> Option<u8> {
    let special = onboard::inputs::route(p, b);
    // Older keypads without a device-specific mapping can expose number
    // keys. Never use that fallback for a physical button handled below.
    let number_pad = (p.family == "Keypad" || onboard::keypad::side(p.pid))
        && matches!(special, Some(onboard::inputs::Route::Keypad(_)));
    if !b.layer_editable(p, false) || (special.is_some() && !number_pad) {
        return None;
    }
    if p.family == "Mouse"
        && let Some(button) = pointer::Button::from_input(b)
    {
        return Some(button as u8);
    }
    keyboard_input(p.model, &b.id)
}
pub fn available(p: &Product, b: &Input) -> bool {
    supported(p) && usage(p, b).is_some()
}

/// Only affects the desktop input source. The device may still have a
/// firmware route for the very same switch.
pub fn protected(p: &Product, b: &Input) -> bool {
    if !matches!(p.family, "Laptop" | "Keyboard") || onboard::inputs::route(p, b).is_some() {
        return false;
    }
    match defaults::binding(p.model, &b.id, false) {
        Some(binding) => {
            binding.kind == ActionKind::Shortcut
                && binding.mods == 0
                && matches!(binding.value, 41|57|70..=72|83|101|224..=231)
        }
        None => matches!(
            b.id.as_str(),
            "KEY_FN"
                | "Esc"
                | "KEY_LEFT_CONTROL"
                | "KEY_RIGHT_CONTROL"
                | "PAUSE"
                | "KEY_PAUSEE"
                | "PRT_SC"
        ),
    }
}

/// The dedicated editor stores physical addresses, including the plate
/// and layer. Project those into the same review as a catalog profile.
pub fn project_mouse(profile: &crate::model::Profile) -> Profiles {
    let p = &crate::catalog::PRODUCTS[&crate::model::WIRED];
    let mut layers = crate::product::Layers::default();
    for b in &p.layout().buttons {
        let Some(id) = crate::catalog::buttons::mouse_id(p, &b.input, &b.view) else {
            continue;
        };
        for (i, layer) in layers.iter_mut().enumerate() {
            let key = u16::from(id) + 256 * i as u16;
            if let Some(binding) = profile.maps.get(&key)
                && binding.kind != ActionKind::SavedSetting
            {
                layer.insert(
                    b.id.clone(),
                    Assignment {
                        binding: binding.clone(),
                        name: profile
                            .macro_names
                            .get(&key)
                            .cloned()
                            .filter(|_| binding.kind.is_macro()),
                    },
                );
            }
        }
    }
    Profiles {
        selected: profile.name.clone(),
        entries: BTreeMap::from([(profile.name.clone(), layers)]),
        ..Profiles::default()
    }
}

type Reports = BTreeMap<u16, [u8; 7]>;
#[derive(Default, Clone, Copy)]
pub struct Sources<'a> {
    pub plate: Option<u8>,
    pub live: Option<(u16, &'a Reports)>,
}
impl Sources<'_> {
    pub fn source(self, p: &Product, b: &Input, assigned: bool) -> Result<Option<u8>> {
        let Some(default) = usage(p, b) else {
            return Ok(None);
        };
        if p.family != "Mouse" {
            return Ok(Some(default));
        }
        let Some(id) = crate::catalog::buttons::mouse_id(p, &b.input, &b.view) else {
            return Ok(Some(default));
        };
        if let Some(count) = self.plate {
            let matches = match id {
                4 | 5 => count == 2,
                64..=75 => count == 12,
                80..=86 => count == 6 || count == 7,
                _ => true,
            };
            if !matches {
                return Ok(None);
            }
        }
        // A switch already playing a firmware macro is not a key press.
        // Never bind a guessed key or try to suppress the macro's output.
        if let Some((_, live)) = self.live {
            let Some(report) = live.get(&u16::from(id)) else {
                // A partial scan must not turn a reviewed button mapping
                // into a DPI-only link. Inactive plates were excluded above.
                ensure!(
                    !assigned,
                    "Could not read {}. Wake the mouse and refresh its assignments.",
                    b.label
                );
                return Ok(None);
            };
            let Some(source) = crate::bindings::Binding::from_report(report) else {
                return Ok(None);
            };
            return Ok(match source.kind {
                ActionKind::Mouse => pointer::Button::from_code(source.value).map(|b| b as u8),
                ActionKind::Shortcut => keyboard_source(&source),
                _ => None,
            });
        }
        Ok(Some(default))
    }
}
pub fn check_source(wheel: bool, kind: ActionKind) -> Result<()> {
    ensure!(
        !wheel
            || !(kind == ActionKind::HyperShift
                || kind == ActionKind::MacroHeld
                || kind.is_turbo()),
        "Wheel steps cannot be held. Choose a single action, repeat or toggle."
    );
    Ok(())
}
pub fn validate(
    p: &Product,
    b: &Input,
    shift: bool,
    a: &Assignment,
    library: &[Sequence],
) -> Result<()> {
    let pulse = momentary(p, b);
    check_source(pulse, a.binding.kind)?;
    ensure!(
        a.binding.kind != ActionKind::Disabled
            || !super::mouse_ports::physical_only(p, b)
            || (!shift && super::mouse_ports::dock_wheel(p.pid, &b.id)),
        "Choose a valid action for this input."
    );
    if a.binding.kind == ActionKind::HyperShift {
        ensure!(!shift, "Use Standard for the Hypershift key");
        return Ok(());
    }
    if a.binding.kind == ActionKind::LocalKeymap {
        ensure!(
            !shift
                && crate::product::keymaps::desktop(p.model)
                && available(p, b)
                && a.name.is_none()
                && crate::bindings::keymaps::Action::from_binding(&a.binding).is_some(),
            "Unsupported keymap switch"
        );
        return Ok(());
    }
    Actions::default().insert(a, library, pulse).map(drop)
}
